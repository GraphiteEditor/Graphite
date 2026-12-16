use super::document::utility_types::document_metadata::LayerNodeIdentifier;
use super::document_locks;
use super::persistent_state::{PersistentStateMessage, PersistentStateMessageContext, PersistentStateMessageHandler};
use super::utility_types::PanelType;
use crate::application::{Environment, generate_uuid};
use crate::consts::DEFAULT_DOCUMENT_NAME;
use crate::messages::animation::TimingInformation;
use crate::messages::dialog::simple_dialogs;
use crate::messages::frontend::utility_types::{ActiveDocumentState, DocumentAccess, DocumentInfo, PersistedState, SessionStatus};
use crate::messages::input_mapper::utility_types::keyboard::{Key, KeysGroup, LabeledShortcut};
use crate::messages::input_mapper::utility_types::macros::action_shortcut;
use crate::messages::input_mapper::utility_types::misc::ActionShortcut;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::DocumentMessageContext;
use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
use crate::messages::portfolio::document::node_graph::document_node_definitions;
use crate::messages::portfolio::document::node_graph::graph_ui;
use crate::messages::portfolio::document_storage_io::{
	DocumentStoreHandle, attach_container, begin_removing_stored_document, join_stored_session, legacy_path, list_stored_documents, load_legacy_document, load_read_only_document,
	load_stored_document, open_document_file, read_stored_save_states, record_saved, remove_stored_document, write_legacy_document,
};
use crate::messages::preferences::SelectionMode;
use crate::messages::prelude::*;
use crate::messages::resource_storage::ResourcesHandle;
use crate::messages::tool::common_functionality::edit_target::EditTarget;
use crate::messages::tool::utility_types::{HintData, ToolType};
use crate::messages::viewport::ToPhysical;
use crate::node_graph_executor::{ExportConfig, NodeGraphExecutor};
use document_container::AsyncContainer;
use document_format::GddV1;
use document_graph_storage::Declarations;
use glam::{DAffine2, DVec2};
use graph_craft::document::NodeId;
use graphene_std::renderer::Quad;
use std::path::Path;
use std::sync::Arc;
use std::vec;

mod browser_tabs;

#[derive(ExtractField)]
pub struct PortfolioMessageContext<'a> {
	pub futures: &'a FutureMessageHandler,
	pub environment: Environment,
	pub ipp: &'a InputPreprocessorMessageHandler,
	pub preferences: &'a PreferencesMessageHandler,
	pub animation: &'a AnimationMessageHandler,
	pub current_tool: &'a ToolType,
	pub tool_edit_target: &'a EditTarget,
	pub tools: &'a ToolMessageHandler,
	pub reset_node_definitions_on_open: bool,
	pub timing_information: TimingInformation,
	pub viewport: &'a ViewportMessageHandler,
	pub resource_storage: &'a ResourceStorageMessageHandler,
}

#[derive(Debug, ExtractField)]
pub struct PortfolioMessageHandler {
	pub documents: HashMap<DocumentId, DocumentMessageHandler>,
	loading_documents: HashMap<DocumentId, DocumentInfo>,
	/// Subset of loading_documents with contents not requested yet.
	deferred_documents: HashSet<DocumentId>,
	/// Only decode one ordinary restored web document at a time. The latest selection goes next.
	opening_deferred: Option<DocumentId>,
	/// A read-only copy's decode is underway, which other decodes wait for so the two don't share the heap.
	read_only_decoding: bool,
	/// The locked tab with a read-only copy waiting for a decode underway to finish.
	view_waiting: Option<DocumentId>,
	/// The selected document until its first frame renders.
	waiting_for_render: Option<DocumentId>,
	/// A document with Save requested before it was decoded, saved once it is.
	save_after_load: Option<DocumentId>,
	/// Owned by another browser tab, so listed in the tab bar but neither saved nor deleted here, and shown only as a read-only copy.
	locked_documents: HashMap<DocumentId, DocumentInfo>,
	/// The requests waiting on each claim underway.
	claiming: HashMap<DocumentId, Vec<String>>,
	/// Kept for rollback until the last checkpoint has reached disk.
	releasing: HashMap<DocumentId, Releasing>,
	/// Closed here, but kept in the stored tab list until their storage is marked for removal, so an interruption can't leave it both unlisted and unmarked.
	removing_documents: HashMap<DocumentId, DocumentInfo>,
	/// Held here but not decoded, with their saved state read from storage instead of taken from the tab list.
	verified_save_states: HashSet<DocumentId>,
	/// The token of each saved state read underway, which handing the document off invalidates.
	save_state_reads: HashMap<DocumentId, u64>,
	save_state_read_token: u64,
	/// Closed here but possibly still in a stale read of the shared index, which mustn't bring them back as locked tabs.
	closed_documents: HashSet<DocumentId>,
	/// Files being opened into containers this instance already holds, which the store listing must not restore.
	opening_files: HashSet<DocumentId>,
	/// A copy of the selected locked tab's document, kept out of `documents` so saving, closing and the shared index don't see it.
	read_only_view: Option<ReadOnlyView>,
	/// Counts read-only decodes, so one superseded by a later selection of the same tab is ignored when it finishes.
	read_only_generation: u64,
	/// The editor stopped while opening these last time, so they're only decoded once opened on purpose.
	held_back: HashSet<DocumentId>,
	document_ids: VecDeque<DocumentId>,
	pub(crate) active_document_id: Option<DocumentId>,
	failed_documents: FailedDocumentsMessageHandler,
	persistent_state: PersistentStateMessageHandler,
	pub fonts: FontsMessageHandler,
	ingest: IngestMessageHandler,
	history: HistoryMessageHandler,
	sync: SyncMessageHandler,
	pub executor: NodeGraphExecutor,
	pub selection_mode: SelectionMode,
	pub reset_node_definitions_on_open: bool,
	pub workspace: WorkspaceMessageHandler,
	document_store: DocumentStoreHandle,
	pending_opens: usize,
	restore_select: Option<DocumentId>,
	store_unavailable: bool,
	/// The persisted session's documents, kept aside until the store listing tells which of them this tab can open.
	restoring_documents: Option<Vec<DocumentInfo>>,
}

#[message_handler_data]
impl MessageHandler<PortfolioMessage, PortfolioMessageContext<'_>> for PortfolioMessageHandler {
	fn process_message(&mut self, message: PortfolioMessage, responses: &mut VecDeque<Message>, context: PortfolioMessageContext) {
		let PortfolioMessageContext {
			futures,
			environment,
			ipp,
			preferences,
			animation,
			current_tool,
			tool_edit_target,
			tools,
			reset_node_definitions_on_open,
			timing_information,
			viewport,
			resource_storage,
		} = context;

		match message {
			// Sub-messages
			PortfolioMessage::Document(message) => {
				let Some(document_id) = self.active_document_id else { return };
				let read_only = self.locked_documents.contains_key(&document_id);
				if read_only && is_history_or_save(&message) {
					self.edit_read_only(document_id, responses);
					return;
				}

				if let Some(document) = shown_document(&mut self.documents, &mut self.read_only_view, document_id) {
					let document_inputs = DocumentMessageContext {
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

					if read_only && document.network_interface.has_deltas() {
						self.edit_read_only(document_id, responses);
					}
				}
			}
			// Restoring the workspace can trigger a write before discovery finishes. The first
			// committed index starts peer synchronization, so wait until the initial claims are known.
			PortfolioMessage::PersistentState(PersistentStateMessage::WriteState) if self.restoring_documents.is_some() => {}
			PortfolioMessage::PersistentState(message) => {
				let context = PersistentStateMessageContext {
					persisted_state: self.persisted_state_snapshot(),
				};
				self.persistent_state.process_message(message, responses, context);
			}
			PortfolioMessage::FailedDocuments(message) => {
				let context = FailedDocumentsMessageContext { document_store: &self.document_store };
				self.failed_documents.process_message(message, responses, context);
			}
			PortfolioMessage::Fonts(message) => {
				let context = FontsMessageContext {
					resource_storage,
					current_time: ipp.time,
				};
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
				let context = SyncMessageContext {
					environment,
					documents: &mut self.documents,
					active_document_id: self.active_document_id,
					resource_storage,
					preferences,
					ipp,
					viewport,
					tools,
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
				self.executor.forget_canvas_images();

				// Tell frontend to load persistent preferences
				responses.add(FrontendMessage::TriggerLoadPreferences);

				responses.add(async {
					document_locks::hold_tab().await;
					Message::NoOp
				});
				responses.add(PersistentStateMessage::ReadState);

				// Initialize the frontend with environment information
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

				// Send the information for tooltips and categories for each node/input.
				responses.add(FrontendMessage::SendUIMetadata {
					node_descriptions: document_node_definitions::collect_node_descriptions(),
					node_types: document_node_definitions::collect_node_types(),
				});

				if let Some(document_id) = self.active_document_id {
					responses.add(PortfolioMessage::SelectDocument { document_id });
				}

				responses.add(DialogMessage::Redisplay);
			}
			PortfolioMessage::DocumentPassMessage { document_id, message } => {
				let read_only = self.locked_documents.contains_key(&document_id);
				if let Some(document) = shown_document(&mut self.documents, &mut self.read_only_view, document_id) {
					let document_inputs = DocumentMessageContext {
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

					if read_only && document.network_interface.has_deltas() {
						self.edit_read_only(document_id, responses);
					}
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
					if let Some(document) = self.documents.get(document_id)
						&& !document.is_auto_saved()
					{
						responses.add(PortfolioMessage::AutoSaveDocument { document_id: *document_id });
					}
				}

				responses.add(PortfolioMessage::GarbageCollectResources);
			}
			PortfolioMessage::AutoSaveDocument { document_id } => {
				let Some(document) = self.documents.get_mut(&document_id) else { return };
				let Some(container) = document.container.clone() else { return };

				document.with_current_state(|document| match write_legacy_document(&container, document) {
					Ok(()) => {
						document.commit_storage_snapshot(&resource_storage.resources_mut());
						document.set_auto_save_state(true);
					}
					Err(error) => {
						document.set_auto_save_state(false);
						log::error!("Autosave of {document_id:?} failed: {error}");
						responses.add(DialogMessage::DisplayDialogError {
							title: "Autosave is not working".to_string(),
							description: format!("Save your documents manually to avoid losing changes.\n\n{error}"),
						});
					}
				});
				responses.add(PersistentStateMessage::WriteState);
			}
			PortfolioMessage::CloseActiveDocumentWithConfirmation => {
				if let Some(document_id) = self.active_document_id {
					responses.add(PortfolioMessage::CloseDocumentWithConfirmation { document_id });
				}
			}
			PortfolioMessage::CloseAllDocuments => {
				if !self.releasing.is_empty() {
					return;
				}
				if self.active_document_id.is_some() {
					responses.add(EventMessage::ToolAbort);
					responses.add(ToolMessage::DeactivateTools);

					// Clear relevant UI layouts if there are no documents
					responses.add(InspectorMessage::Clear);
					responses.add(DocumentMessage::ClearLayersPanel);
					responses.add(DataPanelMessage::ClearLayout);
					HintData::clear_layout(responses);
				}

				let local: Vec<_> = self.document_ids.iter().copied().filter(|&id| self.document_details(id).is_some()).collect();
				local.into_iter().for_each(|document_id| self.remove_stored(document_id, responses));

				responses.add(PortfolioMessage::DestroyAllDocuments);
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			PortfolioMessage::StoredSaveStatesRead { states, then } => {
				for (document_id, token, saved) in states {
					// A read started before the document was handed off may predate changes made elsewhere
					if self.save_state_reads.get(&document_id) != Some(&token) {
						continue;
					}
					self.save_state_reads.remove(&document_id);
					let Some(info) = self.loading_documents.get_mut(&document_id) else { continue };
					info.is_saved &= saved;
					self.verified_save_states.insert(document_id);
				}
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
				responses.add(*then);
			}
			PortfolioMessage::StoredDocumentMarked { document_id, marked } => {
				if !self.removing_documents.contains_key(&document_id) {
					return;
				}
				if marked {
					self.removing_documents.remove(&document_id);
					responses.add(PersistentStateMessage::WriteState);
				} else if document_locks::owns(document_id) {
					// Still held here and listed in the tab list, so the document is restored instead of lost
					Self::storage_error("A closed document's storage couldn't be removed, so it will open again when Graphite next starts.".into(), responses);
				} else {
					// Another tab holds its storage, and with it the tab list's entry for it
					self.removing_documents.remove(&document_id);
				}
			}
			PortfolioMessage::DiscardAllDocuments { confirmed } => {
				let then = PortfolioMessage::DiscardAllDocuments { confirmed: confirmed.clone() }.into();
				if self.verify_save_states(self.document_ids.clone(), then, responses) {
					return;
				}
				// A document may have become unsaved or moved here from another browser tab since the confirmation was shown
				if self.unsaved_document_ids().iter().all(|id| confirmed.contains(id)) {
					responses.add(PortfolioMessage::CloseAllDocuments);
				} else {
					// Asked once the confirmation dialog this answers has closed, since closing it afterward would close the new one
					responses.add(async { PortfolioMessage::CloseAllDocumentsWithConfirmation.into() });
				}
			}
			PortfolioMessage::CloseAllDocumentsWithConfirmation => {
				if self.verify_save_states(self.document_ids.clone(), PortfolioMessage::CloseAllDocumentsWithConfirmation.into(), responses) {
					return;
				}
				if self.unsaved_document_ids().is_empty() {
					responses.add(PortfolioMessage::CloseAllDocuments)
				} else {
					responses.add(DialogMessage::CloseAllDocumentsWithConfirmation)
				}
			}
			PortfolioMessage::CloseDocument { document_id } => {
				if self.document_details(document_id).is_none() {
					return;
				}
				// Is this the last document?
				if self.document_ids.len() == 1 && self.document_ids[0] == document_id {
					// Clear UI layouts that assume the existence of a document
					responses.add(InspectorMessage::Clear);
					responses.add(DocumentMessage::ClearLayersPanel);
					responses.add(DataPanelMessage::ClearLayout);
					HintData::clear_layout(responses);
				}

				// Actually delete the document (delay to delete document is required to let the document and Inspector messages above get processed)
				responses.add(PortfolioMessage::DeleteDocument { document_id });
				self.remove_stored(document_id, responses);

				// Send the new list of document tab names
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			PortfolioMessage::CloseDocumentWithConfirmation { document_id } => {
				if self.verify_save_states([document_id], PortfolioMessage::CloseDocumentWithConfirmation { document_id }.into(), responses) {
					return;
				}
				let Some(info) = self.document_details(document_id) else { return };
				if info.is_saved {
					responses.add(EventMessage::ToolAbort);
					responses.add(PortfolioMessage::CloseDocument { document_id });
					return;
				}

				// A document not loaded yet is asked about without decoding it, which only Save needs
				let loaded = self.documents.contains_key(&document_id);
				let dialog = simple_dialogs::CloseDocumentDialog {
					document_name: info.name,
					document_id,
					loaded,
				};
				dialog.send_dialog_to_frontend(responses);

				// Select the document being closed
				if loaded {
					responses.add(PortfolioMessage::SelectDocument { document_id });
				}
			}
			PortfolioMessage::DeleteDocument { document_id } => {
				if !self.document_ids.contains(&document_id) || self.locked_documents.contains_key(&document_id) {
					return;
				}
				let document_index = self.document_index(document_id);
				self.documents.remove(&document_id);
				self.loading_documents.remove(&document_id);
				self.deferred_documents.remove(&document_id);
				self.document_ids.remove(document_index);
				self.closed_documents.insert(document_id);
				if self.restore_select == Some(document_id) {
					self.restore_select = None;
				}

				if self.document_ids.is_empty() {
					self.active_document_id = None;
					responses.add(MenuBarMessage::SendLayout);
				} else if self.active_document_id == Some(document_id) {
					let document_id = if document_index == self.document_ids.len() {
						// If we closed the last document take the one previous (same as last)
						*self.document_ids.back().unwrap()
					} else {
						// Move to the next tab
						self.document_ids[document_index]
					};
					responses.add(PortfolioMessage::SelectDocument { document_id });
				}
			}
			PortfolioMessage::DestroyAllDocuments => {
				// Empty the list of internal document data
				let closed = self.document_ids.iter().filter(|id| !self.locked_documents.contains_key(id));
				self.closed_documents.extend(closed);
				self.documents.clear();
				self.loading_documents.clear();
				self.deferred_documents.clear();
				self.opening_deferred = None;
				self.waiting_for_render = None;
				self.save_after_load = None;
				self.read_only_view = None;
				self.document_ids.retain(|id| self.locked_documents.contains_key(id));
				self.active_document_id = None;
				self.restore_select = None;
				self.select_after_load(responses);
				responses.add(MenuBarMessage::SendLayout);
				responses.add(PersistentStateMessage::WriteState);
			}
			PortfolioMessage::GarbageCollectResources => {
				if !self.can_collect_resources() {
					return;
				}

				// Resources are shared across tabs and across documents this tab has not opened, so GC needs this to be the only tab and every stored document to be open in it
				let store = self.document_store.clone();
				let open = self.documents.keys().copied().collect::<HashSet<_>>();
				responses.add(async move {
					let all_open = store.list().await.is_ok_and(|keys| keys.into_iter().all(|key| open.contains(&DocumentId(key.0))));
					if all_open && !document_locks::other_tabs_open().await {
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
			PortfolioMessage::SyncBrowserTabs { state } => self.sync_browser_tabs(state, responses),
			PortfolioMessage::ClaimDocument { document_id, request } => self.claim_document(document_id, request, responses),
			PortfolioMessage::DocumentClaimed { document_id, acquired } => self.document_claimed(document_id, acquired, responses),
			PortfolioMessage::CancelClaim { document_id, request } => self.cancel_claim(document_id, request),
			PortfolioMessage::ReleaseDocument { document_id, request } => self.release_document(document_id, request, tools, responses),
			PortfolioMessage::DocumentFlushed { document_id, request, success } => self.document_flushed(document_id, request, success, responses),
			PortfolioMessage::ReleasingDocumentIndexed { document_id, request, index_written } => self.releasing_document_indexed(document_id, request, index_written, resource_storage, responses),
			PortfolioMessage::ViewLockedDocument { document_id } => {
				if let Some(generation) = self.begin_viewing(document_id, responses) {
					let resources = resource_storage.resources_mut();
					responses.add(load_read_only_document(
						self.document_store.clone(),
						document_id,
						generation,
						resources,
						reset_node_definitions_on_open,
						futures.sender(),
					));
				}
			}
			PortfolioMessage::ReadOnlyDocumentLoaded { document_id, generation, document } => self.read_only_document_loaded(document_id, generation, document, responses),
			PortfolioMessage::ReadOnlyCopyEdited { document_id } => {
				if self.read_only_view.as_ref().is_some_and(|view| view.document_id() == document_id) {
					self.edit_read_only(document_id, responses);
				}
			}
			PortfolioMessage::DiscardReadOnlyCopy { document_id } => {
				// Cancel the tool's gesture against the copy, without committing it, so nothing the tool holds reaches the document acquired next
				let discarding = matches!(self.read_only_view, Some(ReadOnlyView::Discarding(id, _)) if id == document_id);
				if discarding && self.active_document_id == Some(document_id) {
					responses.add(TextToolMessage::Discard);
					responses.add(EventMessage::ToolAbort);
					responses.add(PortfolioMessage::DropReadOnlyCopy { document_id });
				}
			}
			PortfolioMessage::DropReadOnlyCopy { document_id } => {
				if matches!(self.read_only_view, Some(ReadOnlyView::Discarding(id, _)) if id == document_id) {
					self.drop_read_only_copy(document_id, responses);
				}
			}
			PortfolioMessage::HoldBackDocument { document_id } => {
				self.held_back.insert(document_id);
			}
			PortfolioMessage::OpenHeldBackDocument { document_id } => {
				if self.held_back.remove(&document_id) {
					responses.add(PortfolioMessage::SelectDocument { document_id });
				}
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
				} = state;

				self.restoring_documents = Some(documents);
				self.restore_select = current_document;
				responses.add(list_stored_documents(self.document_store.clone()));
			}
			PortfolioMessage::StoredDocumentsListed { document_ids, held } => {
				let Some(stored) = document_ids else {
					self.restoring_documents = None;
					self.store_unavailable = true;
					Self::storage_error("The stored documents could not be listed, so they cannot be opened.".to_string(), responses);
					return;
				};
				self.store_unavailable = false;
				let mut stored: HashSet<_> = stored.into_iter().filter(|id| !self.document_ids.contains(id) && !self.opening_files.contains(id)).collect();

				let restoring = self.restoring_documents.take().unwrap_or_default();
				let mut locked: HashSet<_> = held.into_iter().filter(|id| !self.document_ids.contains(id)).collect();
				// Keep both kinds of tabs in session order, including when every document is held elsewhere
				for info in restoring {
					if locked.remove(&info.id) {
						self.document_ids.push_back(info.id);
						self.locked_documents.insert(info.id, info);
					} else if stored.remove(&info.id) {
						self.document_ids.push_back(info.id);
						self.deferred_documents.insert(info.id);
						self.loading_documents.insert(info.id, info);
					}
				}

				// Recover orphaned containers too, in a stable order even if IndexedDB was lost
				let mut unknown: Vec<_> = stored.into_iter().chain(locked.iter().copied()).collect();
				unknown.sort_unstable_by_key(|id| id.0);
				for id in unknown {
					let info = DocumentInfo {
						id,
						name: self.generate_new_document_name(None),
						path: None,
						is_saved: false,
						session: None,
					};
					self.document_ids.push_back(id);
					if locked.contains(&id) {
						self.locked_documents.insert(id, info);
					} else {
						self.deferred_documents.insert(id);
						self.loading_documents.insert(id, info);
					}
				}

				// WebAssembly shares a finite heap across all tabs of this editor. Keep ordinary inactive
				// documents in OPFS. Live sessions must reconnect even if their tab isn't selected.
				for id in self.document_ids.iter().copied() {
					let eager = environment.is_desktop() || self.loading_documents.get(&id).is_some_and(|info| info.session.is_some());
					if eager && !self.held_back.contains(&id) && self.deferred_documents.remove(&id) {
						self.pending_opens += 1;
						responses.add(load_stored_document(
							self.document_store.clone(),
							id,
							resource_storage.resources_mut(),
							reset_node_definitions_on_open,
							futures.sender(),
						));
					}
				}
				if self.active_document_id.is_none() {
					self.select_after_load(responses);
				}
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			PortfolioMessage::StoredDocumentLoaded {
				document_id,
				document,
				gdd,
				declarations,
			} => {
				self.pending_opens = self.pending_opens.saturating_sub(1);
				responses.add(FrontendMessage::UpdateDocumentDecoded { document_id });
				if self.opening_deferred == Some(document_id) {
					self.opening_deferred = None;
					self.resume_waiting_decode(responses);
				}
				let Some(info) = self.loading_documents.remove(&document_id) else {
					// Keep the lock until the last read or migration finishes, then remove exactly once
					responses.add(remove_stored_document(self.document_store.clone(), document_id));
					if self.active_document_id.is_none() || self.restore_select.is_some() {
						self.select_after_load(responses);
					}
					return;
				};

				match document.map(|boxed| *boxed) {
					Some(mut document) => {
						// The legacy file carries no name, so a document the session does not know gets a fresh one.
						document.name = if info.name.trim().is_empty() {
							self.generate_new_document_name(Some(document_id))
						} else {
							info.name
						};
						document.path = info.path;
						// Saved only if both the stored contents and the tab list say so, since either may be outdated
						document.set_save_state(info.is_saved && document.stored_save_state.unwrap_or(false));
						self.load_document(document, document_id, resource_storage.resources_mut(), responses);
						self.attach_storage(document_id, gdd, declarations, resource_storage, preferences, responses);
					}
					None => {
						self.document_ids.retain(|id| *id != document_id);
						self.closed_documents.insert(document_id);
						self.failed_documents.record_failure(document_id, info);
						if self.active_document_id == Some(document_id) {
							self.active_document_id = None;
						}
					}
				}

				if self.active_document_id.is_none() || self.restore_select.is_some() {
					self.select_after_load(responses);
				}
				// Still set only if nothing else was selected meanwhile, so the selection above makes this document active
				if self.save_after_load == Some(document_id) {
					self.save_after_load = None;
					if self.documents.contains_key(&document_id) {
						responses.add(DocumentMessage::SaveDocument);
					}
				}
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

				let mut document = match load_legacy_document(document_serialized_content, &resource_storage.resources_mut(), reset_node_definitions_on_open) {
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
				document.path = document_path;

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
					reset_node_definitions_on_open,
				));
			}
			PortfolioMessage::JoinStoredSession { source } => {
				responses.add(join_stored_session(self.document_store.clone(), source));
			}
			PortfolioMessage::DocumentFileLoaded {
				document_id,
				document_name,
				document_path,
				document,
				gdd,
				declarations,
			} => {
				self.pending_opens = self.pending_opens.saturating_sub(1);
				self.opening_files.remove(&document_id);

				let Some(mut document) = document.map(|boxed| *boxed) else {
					let document_name = opened_document_name(document_name, document_path.as_deref());
					simple_dialogs::FailedToOpenDocumentDialog { document_name }.send_dialog_to_frontend(responses);
					responses.add(remove_stored_document(self.document_store.clone(), document_id));
					return;
				};
				document.set_save_state(true);
				if let Some(container) = &document.container {
					record_saved(container, &document);
				}
				document.name = self.resolve_document_name(opened_document_name(document_name, document_path.as_deref()), None);
				document.path = document_path;

				self.load_document(document, document_id, resource_storage.resources_mut(), responses);
				self.attach_storage(document_id, gdd, declarations, resource_storage, preferences, responses);
				responses.add(PortfolioMessage::SelectDocument { document_id });
			}
			PortfolioMessage::StorageAttached {
				document_id,
				container,
				gdd,
				declarations,
			} => {
				let Some(document) = self.documents.get_mut(&document_id) else {
					// Closed while its storage was opening.
					responses.add(remove_stored_document(self.document_store.clone(), document_id));
					return;
				};
				let Some(container) = container else {
					Self::storage_error("The document's storage could not be opened, so it will not be autosaved.".to_string(), responses);
					return;
				};
				document.container = Some(container);
				self.attach_storage(document_id, gdd, declarations, resource_storage, preferences, responses);
				self.save_if_needed(document_id, responses);
			}
			PortfolioMessage::NextDocument => {
				if let Some(active_document_id) = self.active_document_id {
					let current_index = self.document_index(active_document_id);
					let next_index = (current_index + 1) % self.document_ids.len();
					let next_id = self.document_ids[next_index];

					responses.add(PortfolioMessage::SelectDocument { document_id: next_id });
				}
			}
			PortfolioMessage::PrevDocument => {
				if let Some(active_document_id) = self.active_document_id {
					let len = self.document_ids.len();
					let current_index = self.document_index(active_document_id);
					let prev_index = (current_index + len - 1) % len;
					let prev_id = self.document_ids[prev_index];
					responses.add(PortfolioMessage::SelectDocument { document_id: prev_id });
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

					responses.add(DocumentMessage::AddTransaction);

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
				let new_index = new_index.min(self.document_ids.len().saturating_sub(1));
				let Some(current_index) = self.document_ids.iter().position(|&id| id == document_id) else {
					return;
				};

				if new_index != current_index {
					self.document_ids.remove(current_index);
					self.document_ids.insert(new_index, document_id);

					responses.add(PortfolioMessage::UpdateOpenDocumentsList);

					// Re-send the active document so the frontend recalculates the active tab index after reordering
					if let Some(active_document_id) = self.active_document_id {
						responses.add(self.active_document_status(active_document_id));
					}
				}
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
				#[cfg(not(target_family = "wasm"))]
				let widgets = vec![TextLabel::new("Graphite 1.0.0-RC6").disabled(true).widget_instance()]; // TODO: After the RCs, call this "Graphite (beta) x.y.z"
				#[cfg(target_family = "wasm")]
				let widgets = vec![];

				let row = LayoutGroup::row(widgets);

				responses.add(LayoutMessage::SendLayout {
					layout: Layout(vec![row]),
					layout_target: LayoutTarget::StatusBarInfo,
				});
			}
			PortfolioMessage::SaveDocumentAfterLoading { document_id } => {
				if self.document_details(document_id).is_none() {
					return;
				}
				responses.add(PortfolioMessage::SelectDocument { document_id });
				if self.documents.contains_key(&document_id) {
					responses.add(DocumentMessage::SaveDocument);
				} else {
					self.save_after_load = Some(document_id);
				}
			}
			PortfolioMessage::SelectDocument { document_id } => {
				if self.save_after_load != Some(document_id) {
					self.save_after_load = None;
				}
				// The document we are leaving won't get the pointer up that ends a wire drag in its graph, so abort the drag there before switching
				if self.active_document_id != Some(document_id)
					&& let Some(document) = self.active_document_mut()
				{
					document.node_graph_handler.graph_ui.stop_animations(responses);
					let wire_ended = document.end_node_graph_wire_in_progress(responses);
					if wire_ended {
						responses.add(DocumentMessage::AbortTransaction);
					}
					let network_path = document.selection_network_path().to_vec();
					if wire_ended || document.node_graph_handler.abort_node_drag(&mut document.network_interface, &network_path, responses) {
						responses.add(PortfolioMessage::SelectDocument { document_id });
						return;
					}
				}

				// A copy still being discarded first has the tool's gesture on it canceled, while tools act on it
				if let Some(ReadOnlyView::Discarding(id, _)) = &self.read_only_view
					&& *id != document_id
					&& self.active_document_id == Some(*id)
				{
					responses.add(PortfolioMessage::DiscardReadOnlyCopy { document_id: *id });
					responses.add(PortfolioMessage::SelectDocument { document_id });
					return;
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

				// Only the selected locked tab keeps a read-only copy
				if self.read_only_view.as_ref().is_some_and(|view| view.document_id() != document_id) {
					self.read_only_view = None;
				}
				let locked = self.locked_documents.contains_key(&document_id) && self.document(document_id).is_none();
				let held_back = self.held_back.contains(&document_id) && self.deferred_documents.contains(&document_id);
				if locked || held_back {
					self.select_unloaded(document_id, responses);
					return;
				}

				if self.loading_documents.contains_key(&document_id) {
					if self.opening_deferred.is_none() && !self.read_only_decoding && self.deferred_documents.remove(&document_id) {
						self.opening_deferred = Some(document_id);
						self.pending_opens += 1;
						responses.add(load_stored_document(
							self.document_store.clone(),
							document_id,
							resource_storage.resources_mut(),
							reset_node_definitions_on_open,
							futures.sender(),
						));
					}
					self.active_document_id = Some(document_id);
					self.restore_select = Some(document_id);
					responses.add(MenuBarMessage::SendLayout);
					responses.add(PortfolioMessage::UpdateOpenDocumentsList);
					responses.add(self.active_document_status(document_id));
					if self.deferred_documents.contains(&document_id) {
						responses.add(FrontendMessage::UpdateDocumentLoadProgress {
							document_id,
							stage: "Finishing previous document…".into(),
						});
					}
					return;
				}

				if self.document(document_id).is_none() {
					warn!("Tried to read non existent document");
					return;
				}

				// Set the new active document ID
				self.active_document_id = Some(document_id);
				self.restore_select = None;
				self.waiting_for_render = environment.is_web().then_some(document_id);

				self.end_history_preview_without_panel(responses);

				responses.add(MenuBarMessage::SendLayout);
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
				responses.add(self.active_document_status(document_id));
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

				let Some(document) = self.document_mut(document_id) else {
					warn!("Tried to read non existent document");
					return;
				};
				if !document.is_loaded {
					document.is_loaded = true;
					responses.add(PortfolioMessage::ResolveDocumentResources { document_id });
					responses.add(PortfolioMessage::UpdateDocumentWidgets);
					responses.add(InspectorMessage::Clear);
				}
			}
			PortfolioMessage::RenameDocument { new_name } => {
				let resolved_name = self.resolve_document_name(new_name, self.active_document_id);
				// A document not decoded yet takes the name from its tab list entry when it is
				if let Some(document_id) = self.active_document_id
					&& self.document(document_id).is_none()
					&& let Some(info) = self.loading_documents.get_mut(&document_id)
				{
					info.name = resolved_name;
					responses.add(PortfolioMessage::UpdateOpenDocumentsList);
					return;
				}
				responses.add(DocumentMessage::RenameDocument { new_name: resolved_name });
			}
			PortfolioMessage::SubmitDocumentExport {
				name,
				file_type,
				scale_factor,
				bounds,
				artboard_name,
				artboard_count,
			} => {
				let Some(document) = self.active_document_id.and_then(|id| shown_document(&mut self.documents, &mut self.read_only_view, id)) else {
					return;
				};
				let export_config = ExportConfig {
					name,
					file_type,
					scale_factor,
					bounds,
					artboard_name,
					artboard_count,
				};
				let result = self.executor.submit_document_export(document, export_config);

				if let Err(description) = result {
					responses.add(DialogMessage::DisplayDialogError {
						title: "Unable to export document".to_string(),
						description,
					});
				}
			}
			PortfolioMessage::RenderOverlays { context } => {
				self.executor.submit_overlays(context);

				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WakeNodeRuntime);
			}
			PortfolioMessage::UpdateGraphUi { part } => {
				let Some(document) = self.active_document_id.and_then(|id| shown_document(&mut self.documents, &mut self.read_only_view, id)) else {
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
			PortfolioMessage::SubmitGraphRender { document_id, ignore_hash } => {
				let node_to_inspect = self.node_to_inspect();

				let Some(document) = shown_document(&mut self.documents, &mut self.read_only_view, document_id) else {
					log::error!("Tried to render non-existent document {:?}", document_id);
					return;
				};

				let graph_ui_config = graph_ui::config(document, preferences.graph_wire_style);
				let progress = |stage: &str| FrontendMessage::UpdateDocumentLoadProgress { document_id, stage: stage.into() };
				if graph_ui_config.is_none() && document.resources.awaiting_resources() {
					if self.waiting_for_render == Some(document_id) {
						responses.add(progress("Waiting for linked resources…"));
					}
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
					if self.waiting_for_render == Some(document_id) {
						responses.add(progress("Updating legacy gradients…"));
					}
					return;
				}

				if self.waiting_for_render == Some(document_id) {
					self.waiting_for_render = None;
					responses.add(progress("Rendering artwork…"));
				}

				// TODO: Remove this when we do the SVG rendering with a separate library on desktop, thus avoiding a need for the hole punch.
				// TODO: See #3796.
				#[cfg(not(target_family = "wasm"))]
				responses.add_front(FrontendMessage::UpdateViewportHolePunch {
					active: document.render_mode != graphene_std::vector::style::RenderMode::SvgPreview || graph_ui_config.is_some(),
				});

				let result = self.executor.submit_node_graph_evaluation(
					document,
					document_id,
					physical_resolution,
					scale,
					timing_information,
					node_to_inspect,
					ignore_hash,
					pointer_position,
					graph_ui_config,
				);

				match result {
					Err(description) => {
						responses.add(FrontendMessage::UpdateRenderStatus {
							status: crate::messages::frontend::utility_types::RenderStatus::Error,
						});
						responses.add(DialogMessage::DisplayDialogError {
							title: "Unable to update node graph".to_string(),
							description,
						});
					}
					Ok(message) => responses.add_front(message),
				}
			}
			PortfolioMessage::SubmitEyedropperPreviewRender => {
				use crate::consts::EYEDROPPER_PREVIEW_AREA_RESOLUTION;

				let Some(document_id) = self.active_document_id else { return };
				let Some(document) = shown_document(&mut self.documents, &mut self.read_only_view, document_id) else {
					return;
				};

				let resolution = glam::UVec2::splat(EYEDROPPER_PREVIEW_AREA_RESOLUTION);
				let scale = viewport.scale();

				// The render's pixels are physical, so its half width in logical pixels shrinks with the scale
				let preview_offset_in_viewport = ipp.mouse.position - glam::DVec2::splat(EYEDROPPER_PREVIEW_AREA_RESOLUTION as f64 / 2. / scale);
				let preview_offset_in_viewport = DAffine2::from_translation(preview_offset_in_viewport);

				let document_to_viewport = document.metadata().document_to_viewport;

				let preview_transform = preview_offset_in_viewport.inverse() * document_to_viewport;
				let pointer_position = document_to_viewport.inverse().transform_point2(ipp.mouse.position);

				let result = self
					.executor
					.submit_eyedropper_preview(document, document_id, preview_transform, pointer_position, resolution, scale, timing_information);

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
			PortfolioMessage::PollNodeGraphEvaluation => {
				let Some(document_id) = self.active_document_id else { return };
				let Some(active_document) = shown_document(&mut self.documents, &mut self.read_only_view, document_id) else {
					return;
				};

				let dropped_thumbnails = self.executor.poll_node_graph_evaluation(active_document, document_id, responses);

				// The runtime keeps the thumbnails of only the active document, rendering them all anew when another becomes active
				if !dropped_thumbnails.is_empty() {
					for (_, document) in self.documents.iter_mut().filter(|(id, _)| **id != document_id) {
						document.layers_in_view.forget_thumbnails_in_background(&dropped_thumbnails);
					}
				}
			}
			PortfolioMessage::SubmitInspectContextOverrides { overrides } => {
				self.executor.submit_inspect_context_overrides(overrides);
			}
			PortfolioMessage::SubmitThumbnailsInView => {
				if let Some(document_id) = self.active_document_id
					&& let Some(document) = shown_document(&mut self.documents, &mut self.read_only_view, document_id)
				{
					self.executor.submit_thumbnails_in_view(document, document_id);
				}
			}
			PortfolioMessage::SubmitClipboardSvg { id } => {
				let Some(document) = self
					.active_document_id
					.and_then(|document_id| shown_document(&mut self.documents, &mut self.read_only_view, document_id))
				else {
					responses.add(ClipboardMessage::Rendered { id, svg: None });
					return;
				};
				let selected = document.partition_selection().layers;
				let mut layers = document.metadata().all_layers().filter(|layer| selected.contains(layer)).collect::<Vec<_>>();
				layers.reverse();
				responses.add(self.executor.submit_clipboard_svg(document, id, &layers));
			}
			PortfolioMessage::ToggleResetNodesToDefinitionsOnOpen => {
				self.reset_node_definitions_on_open = !self.reset_node_definitions_on_open;
				responses.add(MenuBarMessage::SendLayout);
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
					document.update_document_widgets(responses, animation.is_playing(), timing_information.animation_time);
				}
			}
			PortfolioMessage::UpdateOpenDocumentsList => {
				self.send_tabs(responses);
				let no_open_documents = self.document_ids.is_empty();
				responses.add(PersistentStateMessage::WriteState);

				if no_open_documents {
					responses.add(PortfolioMessage::RequestWelcomeScreenButtonsLayout);
				}
			}
		}
	}

	fn actions(&self) -> ActionList {
		let mut common = self.workspace.actions();
		if self.active_document_id.is_some() && self.active_document().is_none() {
			common.extend(actions!(PortfolioMessageDiscriminant; NextDocument, PrevDocument));
		}
		common.extend(actions!(IngestMessageDiscriminant; Open));

		// Extend with actions that require an active document
		if let Some(document) = self.active_document() {
			common.extend(document.actions());
			common.extend(actions!(PortfolioMessageDiscriminant;
				CloseActiveDocumentWithConfirmation,
				CloseAllDocuments,
				CloseAllDocumentsWithConfirmation,
				ToggleRulers,
				NextDocument,
				PrevDocument,
			));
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

	pub fn new(executor: NodeGraphExecutor, document_store: Arc<dyn document_container::store::DocumentStore>) -> Self {
		Self {
			documents: Default::default(),
			loading_documents: Default::default(),
			deferred_documents: Default::default(),
			opening_deferred: None,
			read_only_decoding: false,
			view_waiting: None,
			waiting_for_render: None,
			save_after_load: None,
			locked_documents: Default::default(),
			claiming: Default::default(),
			releasing: Default::default(),
			removing_documents: Default::default(),
			verified_save_states: Default::default(),
			save_state_reads: Default::default(),
			save_state_read_token: 0,
			closed_documents: Default::default(),
			opening_files: Default::default(),
			read_only_view: None,
			read_only_generation: 0,
			held_back: Default::default(),
			document_ids: Default::default(),
			active_document_id: Default::default(),
			failed_documents: Default::default(),
			persistent_state: Default::default(),
			fonts: Default::default(),
			ingest: Default::default(),
			history: Default::default(),
			sync: Default::default(),
			executor,
			selection_mode: Default::default(),
			reset_node_definitions_on_open: Default::default(),
			workspace: Default::default(),
			document_store: DocumentStoreHandle::new(document_store),
			pending_opens: Default::default(),
			restore_select: Default::default(),
			store_unavailable: Default::default(),
			restoring_documents: Default::default(),
		}
	}

	#[cfg(test)]
	pub(crate) fn document_store(&self) -> DocumentStoreHandle {
		self.document_store.clone()
	}

	/// The document with this ID as shown here, whether this tab owns it or only views a read-only copy of it.
	pub fn document(&self, document_id: DocumentId) -> Option<&DocumentMessageHandler> {
		self.documents.get(&document_id).or(match &self.read_only_view {
			Some(ReadOnlyView::Shown(id, document) | ReadOnlyView::Discarding(id, document)) if *id == document_id => Some(document.as_ref()),
			_ => None,
		})
	}

	/// The document with this ID as shown here, whether this tab owns it or only views a read-only copy of it.
	pub fn document_mut(&mut self, document_id: DocumentId) -> Option<&mut DocumentMessageHandler> {
		shown_document(&mut self.documents, &mut self.read_only_view, document_id)
	}

	/// The document shown with this ID, along with the fonts and graph executor tools use beside it.
	pub(crate) fn document_with_tool_context(&mut self, document_id: DocumentId) -> Option<(&mut DocumentMessageHandler, &FontsMessageHandler, &NodeGraphExecutor)> {
		let document = shown_document(&mut self.documents, &mut self.read_only_view, document_id)?;
		Some((document, &self.fonts, &self.executor))
	}

	/// Whether the document shown with this ID is a copy of one another browser tab owns.
	pub fn is_read_only(&self, document_id: DocumentId) -> bool {
		self.locked_documents.contains_key(&document_id)
	}

	pub fn active_document(&self) -> Option<&DocumentMessageHandler> {
		self.active_document_id.and_then(|id| self.document(id))
	}

	pub fn active_document_mut(&mut self) -> Option<&mut DocumentMessageHandler> {
		self.active_document_id.and_then(|id| self.document_mut(id))
	}

	pub fn active_document_id(&self) -> Option<DocumentId> {
		self.active_document_id
	}

	pub fn unsaved_document_ids(&self) -> Vec<DocumentId> {
		self.unsaved_documents().map(|details| details.id).collect()
	}

	pub fn unsaved_document_names(&self) -> Vec<String> {
		self.unsaved_documents().map(|details| details.name).collect()
	}

	/// Reads the saved state of documents held here but not decoded, which a tab list read before they were taken over may misreport,
	/// then repeats `then`. Returns whether there were any to read.
	fn verify_save_states(&mut self, document_ids: impl IntoIterator<Item = DocumentId>, then: Message, responses: &mut VecDeque<Message>) -> bool {
		let unverified: Vec<_> = document_ids
			.into_iter()
			.filter(|id| self.loading_documents.contains_key(id) && !self.documents.contains_key(id) && !self.verified_save_states.contains(id))
			.collect();
		if unverified.is_empty() {
			return false;
		}

		// A read already underway keeps its token, so overlapping requests don't keep invalidating each other's reads
		let reads = unverified
			.into_iter()
			.map(|document_id| {
				let token = *self.save_state_reads.entry(document_id).or_insert_with(|| {
					self.save_state_read_token += 1;
					self.save_state_read_token
				});
				(document_id, token)
			})
			.collect();
		responses.add(read_stored_save_states(self.document_store.clone(), reads, then));
		true
	}

	fn unsaved_documents(&self) -> impl Iterator<Item = DocumentInfo> + '_ {
		self.document_ids.iter().filter_map(|id| self.document_details(*id)).filter(|details| !details.is_saved)
	}

	pub fn persisted_state_snapshot(&self) -> PersistedState {
		PersistedState {
			documents: self
				.document_ids
				.iter()
				.filter(|id| !self.locked_documents.contains_key(id) || self.releasing.contains_key(id))
				.filter_map(|id| self.tab_details(*id))
				.chain(self.removing_documents.values().filter(|info| !self.document_ids.contains(&info.id)).cloned())
				.collect(),
			current_document: self
				.active_document_id
				.or(self.restore_select)
				.filter(|id| !self.locked_documents.contains_key(id) && self.document_ids.contains(id)),
			workspace_layout: Some(self.workspace.panel_layout.clone()),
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
			.filter_map(|&id| self.tab_details(id))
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
		}
		self.loading_documents.remove(&document_id);
		self.deferred_documents.remove(&document_id);
		// Finishing a background restore must not interrupt editing in another tab
		if is_new_document || self.active_document_id.is_none_or(|active| active == document_id) {
			let layers_visible = self.workspace.panel_layout.is_panel_visible(PanelType::Layers) && !self.workspace.panel_layout.focus_document;
			new_document.update_layers_panel_control_bar_widgets(layers_visible, responses);
			new_document.update_layers_panel_bottom_bar_widgets(layers_visible, responses);
			if self.active_document().is_some() {
				responses.add(EventMessage::ToolAbort);
				responses.add(ToolMessage::DeactivateTools);
			}
			// TODO: Creating a document when the node graph is open causes the transform in the new document to be incorrect.
			responses.add(DocumentMessage::GraphViewOverlay { open: false });
		}

		self.documents.insert(document_id, new_document);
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
		gdd: Option<Box<GddV1>>,
		declarations: Declarations,
		resource_storage: &ResourceStorageMessageHandler,
		preferences: &PreferencesMessageHandler,
		responses: &mut VecDeque<Message>,
	) {
		let Some(document) = self.documents.get_mut(&document_id) else { return };
		// The person at this device authors the working copy, whoever wrote it last
		let set_user = |gdd: &mut GddV1| {
			let user = document_graph_storage::UserId(preferences.user_id);
			if gdd.session().user() != user
				&& let Err(error) = gdd.set_user(user, document_graph_storage::PeerId(generate_uuid()))
			{
				log::error!("Setting the user of {document_id:?} failed: {error}");
			}
		};
		match gdd {
			Some(mut gdd) => {
				set_user(&mut gdd);
				let resources = resource_storage.resources_mut();
				document.set_storage(*gdd, declarations, resources.storage());
				document.require_whole_document_stage();
				document.commit_storage_snapshot(&resources);
				document.retire_storage_interaction();
			}
			None => {
				let Some(storage) = document.storage_mut() else { return };
				set_user(storage);
			}
		}
		responses.add(SyncMessage::StorageMounted { document_id });
	}

	/// The resources of documents that are not loaded yet are unknown, so GC waits for every load and for a successful store listing.
	fn can_collect_resources(&self) -> bool {
		self.persistent_state.loaded() && self.pending_opens == 0 && self.loading_documents.is_empty() && self.locked_documents.is_empty() && !self.store_unavailable
	}

	fn save_if_needed(&self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		if let Some(document) = self.documents.get(&document_id)
			&& document.container.is_some()
			&& !document.is_auto_saved()
		{
			responses.add(PortfolioMessage::AutoSaveDocument { document_id });
		}
	}

	fn is_restoring(&self, id: DocumentId) -> bool {
		self.loading_documents.contains_key(&id) && !self.deferred_documents.contains(&id)
	}

	/// Removes a closed document's storage. One still being read is only marked now, and removed once its load finishes.
	fn remove_stored(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		if let Some(info) = self.document_details(document_id) {
			self.removing_documents.insert(document_id, info);
		}
		if self.is_restoring(document_id) {
			responses.add(begin_removing_stored_document(self.document_store.clone(), document_id));
		} else {
			responses.add(remove_stored_document(self.document_store.clone(), document_id));
		}
	}

	/// Selects the restored document once it is loaded, or the first document when it failed or the session named none.
	/// Documents this tab can open come first, then ones another tab owns, and last ones held back after a crash.
	fn select_after_load(&mut self, responses: &mut VecDeque<Message>) {
		let listed = |id: &DocumentId| self.document_ids.contains(id);
		let not_held_back = |id: &DocumentId| !self.held_back.contains(id);
		let openable = |id: &DocumentId| not_held_back(id) && !self.locked_documents.contains_key(id);
		let target = self
			.restore_select
			.filter(|id| listed(id) && openable(id))
			.or_else(|| self.document_ids.iter().copied().find(openable))
			.or(self.restore_select.filter(|id| listed(id) && not_held_back(id)))
			.or_else(|| self.document_ids.iter().copied().find(not_held_back))
			.or(self.restore_select.filter(listed))
			.or_else(|| self.document_ids.front().copied());
		let Some(target) = target else {
			self.restore_select = None;
			return;
		};
		if self.documents.contains_key(&target) || self.deferred_documents.contains(&target) || self.locked_documents.contains_key(&target) {
			self.restore_select = None;
			responses.add(PortfolioMessage::SelectDocument { document_id: target });
		} else {
			self.restore_select = Some(target);
		}
	}

	fn storage_error(description: String, responses: &mut VecDeque<Message>) {
		responses.add(DialogMessage::DisplayDialogError {
			title: "Document storage failed".to_string(),
			description,
		});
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
				session: document.storage().and_then(|gdd| match (gdd.role().is_some(), gdd.is_shared()) {
					(true, _) => Some(SessionStatus::Connected),
					(false, true) => Some(SessionStatus::Disconnected),
					(false, false) => None,
				}),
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

/// A document being handed to another browser tab, kept here with its lock until the handoff succeeds or fails.
#[derive(Debug)]
struct Releasing {
	/// The transfer request being answered, so a late reply to an earlier request can't finish this handoff.
	request: String,
	document: DocumentMessageHandler,
}

/// A copy of a document another browser tab owns, decoded so this tab can show it until the first edit moves the document here.
#[derive(Debug)]
enum ReadOnlyView {
	/// Being decoded by the load with this generation.
	Loading(DocumentId, u64),
	Shown(DocumentId, Box<DocumentMessageHandler>),
	/// Edited, and kept only until the active tool's gesture on it has been canceled.
	Discarding(DocumentId, Box<DocumentMessageHandler>),
	/// Its stored files couldn't be decoded, so the tab stays a placeholder until the copy is requested again.
	Unavailable(DocumentId),
}

impl ReadOnlyView {
	fn document_id(&self) -> DocumentId {
		match self {
			Self::Loading(id, _) | Self::Shown(id, _) | Self::Discarding(id, _) | Self::Unavailable(id) => *id,
		}
	}
}

/// The document with this ID as shown here, taking the two fields apart from the rest of the handler so its other fields stay borrowable.
fn shown_document<'a>(documents: &'a mut HashMap<DocumentId, DocumentMessageHandler>, read_only_view: &'a mut Option<ReadOnlyView>, document_id: DocumentId) -> Option<&'a mut DocumentMessageHandler> {
	if documents.contains_key(&document_id) {
		return documents.get_mut(&document_id);
	}
	match read_only_view {
		Some(ReadOnlyView::Shown(id, document) | ReadOnlyView::Discarding(id, document)) if *id == document_id => Some(document.as_mut()),
		_ => None,
	}
}

/// Actions on a read-only copy that change it without recording an edit, or would save its possibly outdated contents.
fn is_history_or_save(message: &DocumentMessage) -> bool {
	matches!(
		message,
		DocumentMessage::Undo
			| DocumentMessage::Redo
			| DocumentMessage::DocumentHistoryBackward
			| DocumentMessage::DocumentHistoryForward
			| DocumentMessage::SaveDocument
			| DocumentMessage::SaveDocumentAs
	)
}

/// Lets the Layers panel brighten the nodes an edit in progress, like a drag, has written to so far.
fn refresh_transaction_edited_nodes(document: &mut DocumentMessageHandler, is_active: bool, responses: &mut VecDeque<Message>) {
	if document.network_interface.update_transaction_edited_nodes() && is_active {
		responses.add(NodeGraphMessage::UpdateLayerPanel);
	}
}

/// The name an opened file gets: the given name, else the file stem of its path, else empty so the portfolio generates one.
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
	async fn peer_index_does_not_preempt_initial_claims() {
		let mut editor = EditorTestUtils::create();
		let info = DocumentInfo {
			id: DocumentId(7),
			name: "Local".into(),
			path: None,
			is_saved: true,
			session: None,
		};
		let portfolio = editor.portfolio_message_handler_mut();
		portfolio.restoring_documents = Some(vec![info.clone()]);
		let state = PersistedState {
			documents: vec![info.clone()],
			..Default::default()
		};
		portfolio.sync_browser_tabs(state, &mut VecDeque::new());
		assert!(portfolio.locked_documents.is_empty());
		assert!(portfolio.document_ids.is_empty());
	}

	fn access_statuses(responses: &[FrontendMessage]) -> Vec<(String, DocumentAccess)> {
		responses
			.iter()
			.filter_map(|message| match message {
				FrontendMessage::TriggerDocumentAccess { request, status, .. } => Some((request.clone(), *status)),
				_ => None,
			})
			.collect()
	}

	#[tokio::test]
	async fn a_stale_index_does_not_bring_back_a_closed_document() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let closed = editor.portfolio_message_handler().active_document_id().unwrap();
		editor.new_document().await;
		let stale = editor.portfolio_message_handler().persisted_state_snapshot();

		editor.handle_message(PortfolioMessage::CloseDocument { document_id: closed }).await;
		editor.handle_message(PortfolioMessage::SyncBrowserTabs { state: stale.clone() }).await;
		let portfolio = editor.portfolio_message_handler();
		assert!(!portfolio.document_ids.contains(&closed));
		assert!(portfolio.locked_documents.is_empty());

		// Once the index confirms the removal, there's nothing left to guard against
		let mut current = stale;
		current.documents.retain(|info| info.id != closed);
		editor.handle_message(PortfolioMessage::SyncBrowserTabs { state: current }).await;
		assert!(editor.portfolio_message_handler().closed_documents.is_empty());
	}

	#[tokio::test]
	async fn a_container_still_being_opened_from_a_file_is_not_restored() {
		let mut editor = EditorTestUtils::create();
		let opening = DocumentId(9);
		let portfolio = editor.portfolio_message_handler_mut();
		portfolio.opening_files.insert(opening);
		portfolio.restoring_documents = Some(Vec::new());

		editor.dispatch(PortfolioMessage::StoredDocumentsListed {
			document_ids: Some(vec![opening]),
			held: Vec::new(),
		});
		let portfolio = editor.portfolio_message_handler();
		assert!(!portfolio.document_ids.contains(&opening));
		assert!(!portfolio.loading_documents.contains_key(&opening));
	}

	#[tokio::test]
	async fn a_document_loaded_after_the_listing_found_it_is_checkpointed_before_release() {
		let mut editor = EditorTestUtils::create();
		let id = DocumentId(9);
		let info = DocumentInfo {
			id,
			name: "Opened".into(),
			path: None,
			is_saved: true,
			session: None,
		};
		let portfolio = editor.portfolio_message_handler_mut();
		portfolio.document_ids.push_back(id);
		portfolio.loading_documents.insert(id, info);
		portfolio.deferred_documents.insert(id);

		editor
			.handle_message(PortfolioMessage::NewDocumentWithId {
				name: "Opened".into(),
				document_id: id,
			})
			.await;
		assert!(!editor.portfolio_message_handler().deferred_documents.contains(&id));

		let responses = editor.dispatch(PortfolioMessage::ReleaseDocument {
			document_id: id,
			request: "transfer".into(),
		});
		assert_eq!(access_statuses(&responses), [("transfer".to_string(), DocumentAccess::Indexing)]);
		let portfolio = editor.portfolio_message_handler();
		assert!(!portfolio.documents.contains_key(&id), "a released document must not stay editable here");
		assert!(portfolio.locked_documents.contains_key(&id));
		assert!(portfolio.releasing.contains_key(&id), "the lock is kept until the tab list is written");

		// A late reply to an earlier request doesn't finish this handoff
		let responses = editor.dispatch(PortfolioMessage::ReleasingDocumentIndexed {
			document_id: id,
			request: "earlier".into(),
			index_written: true,
		});
		assert!(access_statuses(&responses).is_empty());
		assert!(editor.portfolio_message_handler().releasing.contains_key(&id));

		let responses = editor.dispatch(PortfolioMessage::ReleasingDocumentIndexed {
			document_id: id,
			request: "transfer".into(),
			index_written: true,
		});
		assert_eq!(access_statuses(&responses), [("transfer".to_string(), DocumentAccess::Released)]);
		assert!(editor.portfolio_message_handler().releasing.is_empty());
	}

	#[tokio::test]
	async fn a_closed_document_stays_listed_until_its_storage_is_marked_for_removal() {
		let mut editor = EditorTestUtils::create();
		let id = DocumentId(9);
		let info = DocumentInfo {
			id,
			name: "Closed".into(),
			path: None,
			is_saved: false,
			session: None,
		};
		editor.portfolio_message_handler_mut().removing_documents.insert(id, info);
		let listed = |editor: &EditorTestUtils| editor.portfolio_message_handler().persisted_state_snapshot().documents.iter().any(|info| info.id == id);
		assert!(listed(&editor));

		editor.dispatch(PortfolioMessage::StoredDocumentMarked { document_id: id, marked: false });
		assert!(listed(&editor), "unmarked storage stays listed so it reopens with its name");

		editor.dispatch(PortfolioMessage::StoredDocumentMarked { document_id: id, marked: true });
		assert!(!listed(&editor));
	}

	#[tokio::test]
	async fn a_failed_tab_list_write_keeps_the_document_editable_here() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let id = editor.portfolio_message_handler().active_document_id().unwrap();
		let responses = editor.dispatch(PortfolioMessage::ReleaseDocument {
			document_id: id,
			request: "transfer".into(),
		});
		assert_eq!(access_statuses(&responses), [("transfer".to_string(), DocumentAccess::Indexing)]);

		let responses = editor.dispatch(PortfolioMessage::ReleasingDocumentIndexed {
			document_id: id,
			request: "transfer".into(),
			index_written: false,
		});
		assert_eq!(access_statuses(&responses), [("transfer".to_string(), DocumentAccess::Busy)]);
		let portfolio = editor.portfolio_message_handler();
		assert!(portfolio.documents.contains_key(&id));
		assert!(portfolio.releasing.is_empty() && portfolio.locked_documents.is_empty());
	}

	#[tokio::test]
	async fn a_failed_checkpoint_keeps_the_document_editable_here() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let id = editor.portfolio_message_handler().active_document_id().unwrap();
		let portfolio = editor.portfolio_message_handler_mut();
		let info = portfolio.document_details(id).unwrap();
		let document = portfolio.documents.remove(&id).unwrap();
		portfolio.releasing.insert(id, Releasing { request: "transfer".into(), document });
		portfolio.locked_documents.insert(id, info);

		let responses = editor
			.handle_message(PortfolioMessage::DocumentFlushed {
				document_id: id,
				request: "transfer".into(),
				success: false,
			})
			.await;
		assert_eq!(access_statuses(&responses), [("transfer".to_string(), DocumentAccess::Busy)]);
		let portfolio = editor.portfolio_message_handler();
		assert!(portfolio.documents.contains_key(&id));
		assert!(portfolio.releasing.is_empty() && portfolio.locked_documents.is_empty());
		assert_eq!(portfolio.active_document_id, Some(id));
	}

	/// Makes the active document one another tab owns by handing it off, then shows a read-only copy of it.
	async fn view_released_document(editor: &mut EditorTestUtils) -> DocumentId {
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;
		let id = editor.portfolio_message_handler().active_document_id().unwrap();
		editor.dispatch(PortfolioMessage::ReleaseDocument {
			document_id: id,
			request: "transfer".into(),
		});
		editor.dispatch(PortfolioMessage::ReleasingDocumentIndexed {
			document_id: id,
			request: "transfer".into(),
			index_written: true,
		});
		editor.dispatch(PortfolioMessage::ViewLockedDocument { document_id: id });
		id
	}

	async fn stored_files(editor: &EditorTestUtils, id: DocumentId) -> Vec<(String, Vec<u8>)> {
		let container = editor.portfolio_message_handler().document_store().open(document_key(id)).await.unwrap();
		let mut files = Vec::new();
		let mut directories = vec![String::new()];
		while let Some(directory) = directories.pop() {
			for path in container.list(&directory).await.unwrap() {
				let bytes = container.read(&path).await.unwrap().as_slice().to_vec();
				files.push((path, bytes));
			}
			directories.extend(container.list_dirs(&directory).await.unwrap());
		}
		files.sort();
		files
	}

	#[tokio::test]
	async fn a_read_only_copy_shows_the_document_until_its_first_edit() {
		let mut editor = EditorTestUtils::create();
		let id = view_released_document(&mut editor).await;
		let stored = stored_files(&editor, id).await;

		let portfolio = editor.portfolio_message_handler();
		assert!(!portfolio.documents.contains_key(&id), "the copy isn't one of this tab's documents");
		assert!(portfolio.persisted_state_snapshot().documents.iter().all(|info| info.id != id));
		let layers = portfolio.active_document().expect("the copy is shown").metadata().all_layers().count();
		assert!(layers > 0);

		// Selecting and panning don't change the document
		editor.dispatch(DocumentMessage::SelectAllLayers);
		editor.dispatch(NavigationMessage::CanvasPan { delta: (10., 10.).into() });
		assert!(editor.portfolio_message_handler().active_document().is_some());

		// The first edit is dropped with the copy, and the frontend asks for the document instead
		let responses = editor.dispatch(DocumentMessage::DeleteSelectedLayers);
		assert!(access_statuses(&responses).iter().any(|(_, status)| *status == DocumentAccess::Edit));
		assert!(editor.portfolio_message_handler().active_document().is_none());
		assert_eq!(stored_files(&editor, id).await, stored, "viewing must not write to the owner's storage");
	}

	#[tokio::test]
	async fn drawing_on_a_read_only_copy_asks_for_the_document() {
		use crate::messages::input_mapper::utility_types::keyboard::ModifierKeys;
		use crate::messages::input_mapper::utility_types::pointer::{EditorPointerState, MouseKeys, ViewportPosition};

		let mut editor = EditorTestUtils::create();
		view_released_document(&mut editor).await;
		editor.dispatch(ToolMessage::ActivateToolShapeRectangle);

		let pointer = |x: f64, mouse_keys: MouseKeys| EditorPointerState {
			editor_position: ViewportPosition::new(x, x),
			mouse_keys,
			..Default::default()
		};
		let modifier_keys = ModifierKeys::empty();
		let mut responses = Vec::new();
		for message in [
			InputPreprocessorMessage::PointerMove {
				editor_mouse_state: pointer(200., MouseKeys::empty()),
				modifier_keys,
			},
			InputPreprocessorMessage::PointerDown {
				editor_mouse_state: pointer(200., MouseKeys::LEFT),
				modifier_keys,
			},
			InputPreprocessorMessage::PointerMove {
				editor_mouse_state: pointer(300., MouseKeys::LEFT),
				modifier_keys,
			},
			InputPreprocessorMessage::PointerUp {
				editor_mouse_state: pointer(300., MouseKeys::empty()),
				modifier_keys,
			},
		] {
			responses.extend(editor.dispatch(message));
		}

		assert!(access_statuses(&responses).iter().any(|(_, status)| *status == DocumentAccess::Edit));
		assert!(editor.portfolio_message_handler().active_document().is_none(), "the drawn shape went with the copy");
	}

	#[tokio::test]
	async fn undo_on_a_read_only_copy_asks_for_the_document() {
		let mut editor = EditorTestUtils::create();
		view_released_document(&mut editor).await;

		let responses = editor.dispatch(DocumentMessage::Undo);
		assert!(access_statuses(&responses).iter().any(|(_, status)| *status == DocumentAccess::Edit));
		assert!(editor.portfolio_message_handler().active_document().is_none());
	}

	#[tokio::test]
	async fn an_unreadable_document_stays_a_placeholder_until_requested_again() {
		let mut editor = EditorTestUtils::create();
		let id = DocumentId(9);
		let info = DocumentInfo {
			id,
			name: "Missing".into(),
			path: None,
			is_saved: true,
			session: None,
		};
		let portfolio = editor.portfolio_message_handler_mut();
		portfolio.document_ids.push_back(id);
		portfolio.locked_documents.insert(id, info);
		portfolio.active_document_id = Some(id);

		editor.dispatch(PortfolioMessage::ViewLockedDocument { document_id: id });
		assert!(matches!(editor.portfolio_message_handler().read_only_view, Some(ReadOnlyView::Unavailable(view)) if view == id));
		assert!(!editor.portfolio_message_handler().read_only_decoding, "a failed decode lets others start");

		// A read can fail while the owner replaces the file, so asking again tries again
		let responses = editor.dispatch(PortfolioMessage::ViewLockedDocument { document_id: id });
		assert!(responses.iter().any(|message| matches!(
			message,
			FrontendMessage::UpdateActiveDocument {
				state: ActiveDocumentState::LoadingReadOnly,
				..
			}
		)));
		assert!(matches!(editor.portfolio_message_handler().read_only_view, Some(ReadOnlyView::Unavailable(view)) if view == id));
	}

	fn waiting_document(name: &str, id: DocumentId) -> DocumentInfo {
		DocumentInfo {
			id,
			name: name.into(),
			path: None,
			is_saved: true,
			session: None,
		}
	}

	#[tokio::test]
	async fn renaming_a_tab_not_decoded_yet_renames_it_in_the_tab_list() {
		let mut editor = EditorTestUtils::create();
		let id = DocumentId(9);
		let portfolio = editor.portfolio_message_handler_mut();
		portfolio.document_ids.push_back(id);
		portfolio.loading_documents.insert(id, waiting_document("Before", id));
		portfolio.deferred_documents.insert(id);
		portfolio.active_document_id = Some(id);

		editor.dispatch(PortfolioMessage::RenameDocument { new_name: "After".into() });
		assert_eq!(editor.portfolio_message_handler().loading_documents[&id].name, "After");
	}

	#[tokio::test]
	async fn releasing_the_tab_waiting_to_load_shows_it_as_a_placeholder() {
		let mut editor = EditorTestUtils::create();
		let id = DocumentId(9);
		let portfolio = editor.portfolio_message_handler_mut();
		portfolio.document_ids.push_back(id);
		portfolio.loading_documents.insert(id, waiting_document("Waiting", id));
		portfolio.deferred_documents.insert(id);
		portfolio.active_document_id = Some(id);
		portfolio.restore_select = Some(id);

		let responses = editor.dispatch(PortfolioMessage::ReleaseDocument {
			document_id: id,
			request: "transfer".into(),
		});
		assert_eq!(access_statuses(&responses), [("transfer".to_string(), DocumentAccess::Released)]);
		assert!(responses.iter().any(|message| matches!(
			message,
			FrontendMessage::UpdateActiveDocument {
				state: ActiveDocumentState::Locked,
				..
			}
		)));
		let portfolio = editor.portfolio_message_handler();
		assert!(portfolio.restore_select.is_none(), "it no longer waits for its turn to load");
		assert!(portfolio.locked_documents.contains_key(&id));
	}

	#[tokio::test]
	async fn a_read_only_copy_waits_for_the_decode_underway() {
		let mut editor = EditorTestUtils::create();
		let locked = DocumentId(9);
		let portfolio = editor.portfolio_message_handler_mut();
		portfolio.document_ids.push_back(locked);
		portfolio.locked_documents.insert(locked, waiting_document("Locked", locked));
		portfolio.active_document_id = Some(locked);
		portfolio.opening_deferred = Some(DocumentId(8));

		editor.dispatch(PortfolioMessage::ViewLockedDocument { document_id: locked });
		let portfolio = editor.portfolio_message_handler_mut();
		assert!(portfolio.read_only_view.is_none() && !portfolio.read_only_decoding);
		assert_eq!(portfolio.view_waiting, Some(locked));

		// Once the decode underway finishes, the copy's starts
		portfolio.opening_deferred = None;
		let mut responses = VecDeque::new();
		portfolio.resume_waiting_decode(&mut responses);
		assert!(
			responses
				.iter()
				.any(|message| matches!(message, Message::Portfolio(PortfolioMessage::ViewLockedDocument { document_id }) if *document_id == locked))
		);
	}

	#[tokio::test]
	async fn every_request_made_during_a_claim_gets_its_answer() {
		let mut editor = EditorTestUtils::create();
		let id = DocumentId(9);
		let info = DocumentInfo {
			id,
			name: "Elsewhere".into(),
			path: None,
			is_saved: true,
			session: None,
		};
		let portfolio = editor.portfolio_message_handler_mut();
		portfolio.document_ids.push_back(id);
		portfolio.locked_documents.insert(id, info);
		portfolio.claiming.insert(id, vec!["first".into()]);

		let mut responses = VecDeque::new();
		portfolio.claim_document(id, "second".into(), &mut responses);
		assert!(responses.is_empty(), "the claim underway answers the second request too");

		portfolio.document_claimed(id, false, &mut responses);
		let statuses: Vec<_> = responses
			.into_iter()
			.filter_map(|message| match message {
				Message::Frontend(FrontendMessage::TriggerDocumentAccess { request, status, .. }) => Some((request, status)),
				_ => None,
			})
			.collect();
		assert_eq!(statuses, [("first".to_string(), DocumentAccess::Held), ("second".to_string(), DocumentAccess::Held)]);
		assert!(portfolio.locked_documents.contains_key(&id));
	}

	#[tokio::test]
	async fn a_held_document_restores_as_a_locked_tab() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let source = editor.portfolio_message_handler().active_document_id().unwrap();

		let held = DocumentId(7);
		let info = DocumentInfo {
			id: held,
			name: "Elsewhere".into(),
			path: None,
			is_saved: true,
			session: None,
		};
		editor.portfolio_message_handler_mut().restoring_documents = Some(vec![info]);
		editor
			.handle_message(PortfolioMessage::StoredDocumentsListed {
				document_ids: Some(vec![source]),
				held: vec![held],
			})
			.await;
		let portfolio = editor.portfolio_message_handler();
		assert!(portfolio.document_ids.contains(&held) && !portfolio.loading_documents.contains_key(&held));
		assert_eq!(portfolio.locked_documents[&held].name, "Elsewhere");
		assert!(portfolio.persisted_state_snapshot().documents.iter().all(|doc| doc.id != held));
	}

	#[tokio::test]
	async fn a_held_session_is_joined_through_its_manifest_id() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let source = editor.portfolio_message_handler().active_document_id().unwrap();
		let document_id = editor.active_document().storage().unwrap().manifest().document_id;
		let token = peer_transport::SessionToken::for_document(document_id).to_string();

		let message = join_stored_session(editor.portfolio_message_handler().document_store(), source).await;
		assert_eq!(message, SyncMessage::Join { token }.into());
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
}
